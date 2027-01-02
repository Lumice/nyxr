//! Translates messages and shows each translation under its message.
//!
//! One message is translated from the hover bar or its menu. The button at the
//! top of a channel translates the messages on screen there, and those that come
//! on screen later by scrolling or arriving, until it is pressed again. Nothing
//! is translated in a channel that isn't open.
//!
//! Only the text of messages being translated leaves this computer, sent to
//! Google Translate without anything about the account. Nothing is sent before
//! someone asks for it, and what is hidden here stays so.
mod plain;
mod words;
pub(crate) use words::Words;

use crate::app::{Act, App, Popup};
use crate::canvas::Rect;
use crate::model::{Id, Message, Snapshot};
use crate::net::{Ev, Tx};
use crate::view::{Face, Part, Pk};
pub(crate) use plain::english;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// Never send a partial message or replace a draft with part of it.
pub(crate) const LIMIT: usize = 4500;
/// How many translations are kept before the oldest are dropped.
const KEEP: usize = 600;
/// A pause between queued requests, so a busy channel isn't refused.
const PACE: Duration = Duration::from_millis(300);
/// How many can go at that pace, and how long until each may go again after that.
const BURST: u32 = 12;
const RESERVED: u32 = 3;
const REFILL: Duration = Duration::from_secs(4);
/// How long a message is on screen before it's asked about. What is scrolled past isn't.
const SETTLE: Duration = Duration::from_millis(900);
/// Lets a few requests go at once, and then only a steady trickle.
struct Budget {
    left: u32,
    at: Instant,
}

impl Budget {
    /// Takes one, or says how long until there is one.
    fn take(&mut self, now: Instant, manual: bool) -> Option<Duration> {
        while self.left < BURST && now.saturating_duration_since(self.at) >= REFILL {
            (self.left, self.at) = (self.left + 1, self.at + REFILL);
        }
        if self.left == BURST {
            self.at = now;
        }
        let reserve = if manual { 0 } else { RESERVED };
        if self.left <= reserve {
            return Some(REFILL * (reserve - self.left + 1) - now.saturating_duration_since(self.at));
        }
        self.left -= 1;
        None
    }
}
/// What is said while the service refuses. Nothing is asked of it meanwhile.
pub(crate) const REFUSED: &str = "Google is refusing for now. It's tried again by itself";

/// Languages to translate into, by name and code.
pub(crate) const LANGS: &[(&str, &str)] = &[
    ("English", "en"),
    ("Arabic", "ar"),
    ("Chinese (Simplified)", "zh-CN"),
    ("Chinese (Traditional)", "zh-TW"),
    ("Dutch", "nl"),
    ("Filipino", "tl"),
    ("French", "fr"),
    ("German", "de"),
    ("Hindi", "hi"),
    ("Indonesian", "id"),
    ("Italian", "it"),
    ("Japanese", "ja"),
    ("Korean", "ko"),
    ("Polish", "pl"),
    ("Portuguese", "pt"),
    ("Russian", "ru"),
    ("Spanish", "es"),
    ("Swedish", "sv"),
    ("Thai", "th"),
    ("Turkish", "tr"),
    ("Ukrainian", "uk"),
    ("Vietnamese", "vi"),
];

/// Where a tour finds its own translator.
pub static TOUR: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

/// How long nothing is asked after a refusal, which grows while it goes on.
#[derive(Default)]
struct Hold {
    until: Option<Instant>,
    times: usize,
}

impl Hold {
    fn left(&self, now: Instant) -> Option<Duration> {
        self.until.map(|u| u.saturating_duration_since(now)).filter(|d| !d.is_zero())
    }

    fn refused(&mut self, now: Instant) {
        // Several asked at once count as one.
        if self.left(now).is_none() {
            let minutes = [2, 5, 15, 30, 60][self.times.min(4)];
            self.until = Some(now + Duration::from_secs(minutes * 60));
            self.times += 1;
        }
    }
}

enum State {
    /// Quiet ones show nothing until there is something worth showing.
    Waiting {
        ticket: Arc<()>,
        quiet: bool,
        attempts: u32,
    },
    Done {
        text: String,
        from: String,
        quiet: bool,
    },
    Failed {
        why: String,
    },
    Retry {
        at: Instant,
        attempts: u32,
    },
}

fn quiet_wait(attempts: u32) -> Duration {
    Duration::from_secs(5 << attempts.saturating_sub(1).min(5))
}

struct Job {
    // Only the waiting message or draft owns this. Dropping it cancels the job.
    ticket: Weak<()>,
    id: Option<Id>,
    ask: (String, String),
    /// When it was asked for. Those asked for by hand don't wait.
    quiet: Option<Instant>,
}

const QUEUED: usize = 64;
const QUIET_QUEUED: usize = 56;

#[derive(Default)]
struct Pending {
    closed: bool,
    manual: VecDeque<Job>,
    quiet: VecDeque<Job>,
}

#[derive(Default)]
struct Jobs {
    pending: Mutex<Pending>,
    wake: Condvar,
}

impl Jobs {
    fn put(&self, job: Job) -> Result<(), Job> {
        let mut p = self.pending.lock().unwrap();
        p.quiet.retain(|j| j.ticket.strong_count() != 0);
        p.manual.retain(|j| j.ticket.strong_count() != 0);
        if p.closed || p.manual.len() + p.quiet.len() >= QUEUED || job.quiet.is_some() && p.quiet.len() >= QUIET_QUEUED
        {
            return Err(job);
        }
        if job.quiet.is_some() {
            p.quiet.push_back(job);
        } else {
            p.manual.push_back(job);
        }
        self.wake.notify_one();
        Ok(())
    }

    fn next(&self, mut wait: impl FnMut(&Job) -> Option<Duration>) -> Option<Job> {
        let mut p = self.pending.lock().unwrap();
        while !p.closed {
            let jobs = if p.manual.is_empty() { &mut p.quiet } else { &mut p.manual };
            match jobs.front() {
                Some(job) if job.ticket.strong_count() == 0 => {
                    jobs.pop_front();
                }
                Some(job) => match wait(job) {
                    None => return jobs.pop_front(),
                    Some(delay) => p = self.wake.wait_timeout(p, delay).unwrap().0,
                },
                None => p = self.wake.wait(p).unwrap(),
            }
        }
        None
    }

    fn close(&self) {
        self.pending.lock().unwrap().closed = true;
        self.wake.notify_one();
    }
}

struct Queue(Arc<Jobs>);

impl Drop for Queue {
    fn drop(&mut self) {
        self.0.close();
    }
}

#[derive(Default)]
pub struct Translations {
    map: HashMap<Id, State>,
    order: Vec<Id>,
    /// One request at a time, including drafts.
    queue: Option<Queue>,
    hold: Arc<Mutex<Hold>>,
    /// Whether a quiet failure was already said, until the next success.
    said: bool,
    /// Messages on screen with nothing to translate, so they aren't read again.
    nothing: HashSet<Id>,
    /// When what was refused is tried again.
    pub(crate) again: Option<Instant>,
    /// The next retry among messages on screen.
    quiet_at: Option<Instant>,
}

impl Translations {
    pub fn has(&self, id: Id) -> bool {
        self.map.contains_key(&id)
    }

    /// A message says something else now, or is gone.
    pub fn forget(&mut self, id: Id) {
        self.nothing.remove(&id);
        if self.map.remove(&id).is_some() {
            self.order.retain(|o| *o != id);
        }
    }

    #[cfg(test)]
    pub fn wait_for(&mut self, id: Id, quiet: bool) -> Weak<()> {
        self.order.push(id);
        let ticket = Arc::new(());
        let reply = Arc::downgrade(&ticket);
        self.map.insert(id, State::Waiting { quiet, ticket, attempts: 0 });
        reply
    }

    pub(crate) fn detected(&self, id: Id) -> Option<&str> {
        match self.map.get(&id)? {
            State::Done { from, .. } if from != "auto" => Some(from),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn failed(&self, id: Id) -> bool {
        matches!(self.map.get(&id), Some(State::Failed { .. } | State::Retry { .. }))
    }

    fn held(&self) -> Option<Duration> {
        self.hold.lock().unwrap_or_else(|e| e.into_inner()).left(Instant::now())
    }

    fn queue(&mut self, tx: &Tx) -> &Jobs {
        &self
            .queue
            .get_or_insert_with(|| {
                let jobs = Arc::new(Jobs::default());
                let recv = jobs.clone();
                let tx = tx.clone();
                let hold = self.hold.clone();
                if !crate::net::spawn("translate", move || {
                    let mut known: HashMap<_, (String, String)> = HashMap::new();
                    let mut pace = Instant::now();
                    let mut budget = Budget { left: BURST, at: pace };
                    let held = || hold.lock().unwrap_or_else(|e| e.into_inner()).left(Instant::now()).is_some();
                    while let Some(Job { id, ask, ticket, .. }) = recv.next(|j| {
                        let now = Instant::now();
                        let at = j.quiet.map_or(pace, |since| pace.max(since + SETTLE));
                        if at > now {
                            return Some(at - now);
                        }
                        if j.id.is_some() && known.contains_key(&j.ask) || held() {
                            return None;
                        }
                        budget.take(now, j.quiet.is_none())
                    }) {
                        if ticket.strong_count() == 0 {
                            continue;
                        }
                        if id.is_some() {
                            if let Some(got) = known.get(&ask) {
                                tx(Ev::Translated(id, ticket, Ok(got.clone())));
                                continue;
                            }
                        }
                        let got = if held() { Err(REFUSED.into()) } else { fetch(&ask.0, &ask.1) };
                        if let Ok(t) = &got {
                            *hold.lock().unwrap_or_else(|e| e.into_inner()) = Hold::default();
                            if id.is_some() {
                                if known.len() >= KEEP {
                                    known.clear();
                                }
                                known.insert(ask, t.clone());
                            }
                        } else if matches!(&got, Err(e) if e == REFUSED) {
                            hold.lock().unwrap_or_else(|e| e.into_inner()).refused(Instant::now());
                        }
                        tx(Ev::Translated(id, ticket, got));
                        if !held() {
                            pace = Instant::now() + PACE;
                        }
                    }
                }) {
                    jobs.close();
                }
                Queue(jobs)
            })
            .0
    }
}

/// The language to translate into, such as "en", read from `translate_to`.
pub fn target(t: &toml::Table) -> String {
    let s = t.get("translate_to").and_then(|v| v.as_str()).unwrap_or("en").trim();
    let ok = !s.is_empty() && s.len() <= 12 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if ok {
        s.to_string()
    } else {
        "en".into()
    }
}

/// The channels translated as messages arrive, read from `translate_channels`.
pub fn channels(t: &toml::Table) -> HashSet<Id> {
    let list = t.get("translate_channels").and_then(|v| v.as_array());
    list.into_iter().flatten().filter_map(|v| v.as_str()?.parse().ok()).collect()
}

pub fn save_channels(set: &HashSet<Id>, t: &mut toml::Table) {
    let mut ids: Vec<String> = set.iter().map(Id::to_string).collect();
    ids.sort();
    t.insert("translate_channels".into(), ids.into());
}

pub(crate) fn same_language(from: &str, to: &str) -> bool {
    let base = |s: &str| s.split('-').next().unwrap_or(s).to_ascii_lowercase();
    base(from) == base(to)
}

impl App {
    pub(crate) fn stop_translating(&mut self) {
        self.translations = Translations::default();
        self.sendtr = Default::default();
        self.lay.clear();
    }

    pub(crate) fn leave_translations(&mut self) {
        for id in std::mem::take(&mut self.translations.order) {
            self.lay.forget(id);
        }
        self.translations.again = None;
        self.translations.quiet_at = None;
        self.translations.map.clear();
        self.translations.nothing.clear();
        self.sendtr.cancel();
    }

    /// What a message says, as it reads here, or None if there is nothing to translate.
    pub(crate) fn translatable(&self, m: &Message) -> Option<Words> {
        let hidden = m.webhook_id == 0 && self.d.blocked(m.author.id) && !self.revealed.contains(&m.id);
        if m.channel_id != self.chan
            || !self.cfg.display.translate
            || crate::system::is(m.kind)
            || m.source_deleted()
            || hidden
        {
            return None;
        }
        Words::message(self, m).filter(|w| w.query.chars().count() <= LIMIT)
    }

    /// Offers to translate what a message says, or to hide its translation.
    pub fn translate_here_item(&self, m: &Message) -> Option<(String, Act)> {
        if !self.cfg.display.translate {
            return None;
        }
        let dismiss = Act::Untranslate(m.id);
        match self.translations.map.get(&m.id) {
            Some(State::Done { from, quiet, .. }) if same_language(from, &self.cfg.translate_to) => {
                (!*quiet).then(|| ("Dismiss language notice".into(), dismiss))
            }
            Some(State::Done { .. }) => Some(("Hide translation".into(), dismiss)),
            Some(State::Waiting { quiet: false, .. }) => Some(("Cancel translation".into(), dismiss)),
            Some(State::Failed { .. }) => Some(("Dismiss translation error".into(), dismiss)),
            _ => {
                self.translatable(m)?;
                Some(("Translate with Google".into(), Act::Translate(m.id)))
            }
        }
    }

    /// Whether the channel is translated as messages arrive.
    pub fn auto_translated(&self, chan: Id) -> bool {
        self.cfg.display.translate && self.cfg.translate_channels.contains(&chan)
    }

    fn note(&mut self, id: Id, state: State) {
        let tr = &mut self.translations;
        tr.order.retain(|o| *o != id);
        tr.order.push(id);
        tr.map.insert(id, state);
        while tr.order.len() > KEEP {
            let old = tr.order.remove(0);
            tr.map.remove(&old);
            self.lay.forget(old);
        }
        // Waiting quietly shows nothing, so the layout stands.
        if !matches!(self.translations.map.get(&id), Some(State::Waiting { quiet: true, .. })) {
            self.lay.forget(id);
        }
    }

    /// The hover bar and menu button: translates one message now.
    pub fn translate(&mut self, id: Id) {
        if matches!(self.translations.map.get(&id), Some(State::Done { .. } | State::Waiting { quiet: false, .. })) {
            return;
        }
        let Some(m) = self.find_message(id) else { return };
        let Some(text) = self.translatable(&m) else {
            return self.say("There's no text to translate.");
        };
        self.ask_translation(id, text.query, false);
        self.all();
    }

    fn ask_translation(&mut self, id: Id, text: String, quiet: bool) {
        let ticket = Arc::new(());
        let reply = Arc::downgrade(&ticket);
        let attempts = match self.translations.map.get(&id) {
            Some(State::Retry { attempts, .. }) if quiet => *attempts,
            _ => 0,
        };
        self.note(id, State::Waiting { quiet, ticket, attempts });
        self.queue_translation(Some(id), reply, text, self.cfg.translate_to.clone(), quiet);
    }

    pub(crate) fn queue_translation(
        &mut self,
        id: Option<Id>,
        ticket: Weak<()>,
        text: String,
        to: String,
        quiet: bool,
    ) {
        if cfg!(test) || self.headless && TOUR.get().is_none() {
            // Unit tests supply answers directly. Tours use the local server.
            return;
        }
        let job = Job { id, ticket, ask: (text, to), quiet: quiet.then(Instant::now) };
        if let Err(job) = self.translations.queue(&self.net.tx).put(job) {
            self.translated(id, job.ticket, Err("The translation queue is busy. Try again.".into()));
        }
    }

    pub(crate) fn translate_shown(&mut self, ids: HashSet<Id>) {
        let tr = &mut self.translations;
        tr.quiet_at = None;
        tr.map.retain(|id, state| !matches!(state, State::Waiting { quiet: true, .. }) || ids.contains(id));
        tr.order.retain(|id| tr.map.contains_key(id));
    }

    /// Queues a message to be translated quietly, unless it already is or reads as it should.
    pub(crate) fn translate_quietly(&mut self, m: &Message, now: Instant) {
        if m.channel_id != self.chan || !self.auto_translated(self.chan) {
            return;
        }
        let tr = &self.translations;
        if tr.held().is_some() {
            self.try_again_later();
            return;
        }
        if tr.nothing.contains(&m.id) || m.author.id == self.d.me.id {
            return;
        }
        match tr.map.get(&m.id) {
            Some(State::Retry { at, .. }) if *at > now => {
                self.retry_quietly_at(*at);
                return;
            }
            Some(State::Retry { .. }) | None => {}
            Some(_) => return,
        }
        let to_english = same_language(&self.cfg.translate_to, "en");
        let Some(text) = self.translatable(m).filter(|t| !to_english || !english(&t.query)) else {
            if self.translations.nothing.len() >= KEEP {
                self.translations.nothing.clear();
            }
            self.translations.nothing.insert(m.id);
            return;
        };
        self.ask_translation(m.id, text.query, true);
    }

    pub fn untranslate(&mut self, id: Id) {
        self.translations.forget(id);
        if self.auto_translated(self.chan) {
            if self.translations.nothing.len() >= KEEP {
                self.translations.nothing.clear();
            }
            self.translations.nothing.insert(id);
        }
        self.lay.forget(id);
        self.all();
    }

    /// The button at the top of a channel: turns translating it on or off.
    pub fn translate_channel(&mut self, chan: Id) {
        if !self.cfg.display.translate || chan != self.chan {
            return;
        }
        if self.cfg.translate_channels.remove(&chan) {
            self.leave_translations();
            self.cfg.save();
            self.say("Translating off");
        } else {
            let dm = self.d.channels.get(&chan).is_some_and(|c| c.is_dm());
            let what = if dm { "DMs" } else { "messages" };
            let ask = format!("Send visible {what} here to Google until turned off");
            let items = vec![(ask, Act::StartTranslating(chan)), ("Cancel".into(), Act::Close)];
            self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
        }
        self.all();
    }

    pub fn start_translating(&mut self, chan: Id) {
        if self.cfg.display.translate && chan == self.chan && self.d.channels.get(&chan).is_some_and(|c| c.has_text()) {
            self.cfg.translate_channels.insert(chan);
            self.cfg.save();
            self.say(format!("Translating into {}", language(&self.cfg.translate_to)));
        }
    }

    /// The languages to read in, from right-clicking a button.
    pub fn translate_menu(&mut self) {
        if !self.cfg.display.translate {
            return;
        }
        let now = self.cfg.translate_to.clone();
        let items: Vec<(String, Act)> = LANGS
            .iter()
            .map(|(name, code)| {
                let mark = if now == *code { "✓ " } else { "" };
                (format!("{mark}{name}"), Act::TranslateTo(code.to_string()))
            })
            .collect();
        self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
        self.all();
    }

    pub fn translate_to(&mut self, lang: String) {
        if !self.cfg.display.translate {
            return;
        }
        self.popup = None;
        self.leave_translations();
        self.cfg.translate_to = lang;
        self.cfg.save();
        self.say(format!("Translating into {}", language(&self.cfg.translate_to)));
    }

    pub fn translated(&mut self, id: Option<Id>, ticket: Weak<()>, got: Result<(String, String), String>) {
        if !self.cfg.display.translate || ticket.strong_count() == 0 {
            return;
        }
        let Some(id) = id else { return self.draft_translated(got) };
        let Some(State::Waiting { quiet, ticket: current, attempts }) = self.translations.map.get(&id) else { return };
        let (quiet, attempts) = (*quiet, *attempts);
        if !ticket.ptr_eq(&Arc::downgrade(current)) || quiet && !self.auto_translated(self.chan) {
            return;
        }
        let Some(words) = self.find_message(id).and_then(|m| self.translatable(&m)) else {
            self.translations.forget(id);
            return;
        };
        let got = got.and_then(|(text, from)| {
            words.restore(&text).map(|(s, _)| (s, from)).ok_or_else(|| "Some parts of the message were lost.".into())
        });
        let state = match got {
            Ok((text, from)) => {
                self.translations.said = false;
                State::Done { text, from, quiet }
            }
            Err(why) => {
                let refused = why == REFUSED;
                if refused {
                    self.try_again_later();
                }
                if quiet && !self.translations.said {
                    self.translations.said = true;
                    match refused {
                        true => self.say("Google isn't translating for now. Will retry."),
                        false => self.say(format!("Couldn't translate some messages: {why}")),
                    }
                }
                if quiet && refused {
                    // Asked for again if it's on screen when the wait is over.
                    self.translations.map.remove(&id);
                    self.translations.order.retain(|o| *o != id);
                    return;
                }
                if quiet {
                    let attempts = attempts.saturating_add(1);
                    let at = Instant::now() + quiet_wait(attempts);
                    self.retry_quietly_at(at);
                    State::Retry { at, attempts }
                } else {
                    State::Failed { why }
                }
            }
        };
        self.translations.map.insert(id, state);
        self.lay.forget(id);
        self.all();
    }

    fn try_again_later(&mut self) {
        let now = Instant::now();
        if self.translations.again.is_some_and(|t| t > now) {
            return;
        }
        let wait = self.translations.held().unwrap_or(Duration::from_secs(120)) + Duration::from_secs(1);
        self.translations.again = Some(now + wait);
    }

    fn retry_quietly_at(&mut self, at: Instant) {
        let tr = &mut self.translations;
        tr.quiet_at = Some(tr.quiet_at.map_or(at, |t| t.min(at)));
    }

    pub(crate) fn translation_wake(&self) -> Option<Instant> {
        if self.voice.hidden || !self.reading_chat() || !self.cfg.display.translate || self.offline.is_some() {
            return None;
        }
        self.translations.again.into_iter().chain(self.translations.quiet_at).min()
    }

    /// After a wait, drawing asks for visible messages again.
    pub(crate) fn translate_again(&mut self, now: Instant) {
        if self.translation_wake().is_none_or(|t| t > now) {
            return;
        }
        if self.translations.quiet_at.is_some_and(|t| t <= now) {
            self.translations.quiet_at = None;
            self.all();
        }
        if self.translations.again.is_none_or(|t| t > now) {
            return;
        }
        self.translations.again = None;
        let tr = &self.translations;
        let ids: Vec<Id> = (tr.order.iter().copied())
            .filter(|id| matches!(tr.map.get(id), Some(State::Failed { why }) if why == REFUSED))
            .collect();
        for id in ids {
            let Some(text) = self.find_message(id).and_then(|m| self.translatable(&m)) else { continue };
            self.ask_translation(id, text.query, false);
        }
        self.all();
    }

    fn find_message(&self, id: Id) -> Option<Message> {
        self.logs.get(&self.chan)?.msgs.iter().find(|m| m.id == id).cloned()
    }

    /// Lays out the translation under a message's own text, if it has one. Gives the y below it.
    pub(crate) fn translation_parts(&mut self, out: &mut Vec<Part>, msg: Id, x: i32, y: i32, w: i32, guild: Id) -> i32 {
        if !self.cfg.display.translate {
            return y;
        }
        let Some(state) = self.translations.map.get(&msg) else { return y };
        let to = &self.cfg.translate_to;
        let (label, text) = match state {
            State::Waiting { quiet: true, .. } | State::Retry { .. } => return y,
            State::Done { from, quiet: true, .. } if same_language(from, to) => return y,
            State::Waiting { .. } => ("Translating…".to_string(), None),
            State::Failed { why } => (format!("Couldn't translate: {why}"), None),
            State::Done { from, .. } if same_language(from, to) => (format!("Already in {}", language(to)), None),
            State::Done { text, from, .. } => (format!("Translated from {}", language(from)), Some(text.clone())),
        };
        let c = self.theme.colors.clone();
        let r = Rect::new(x, y + self.px(2.0), w, self.px(20.0));
        out.push(Part { r, k: Pk::Label(label, Face::Small, c.muted), act: None });
        let Some(text) = text else { return r.bottom() };
        let start = r.bottom();
        let dx = self.px(12.0);
        let s = Snapshot { content: text, ..Default::default() };
        let end = self.body(out, &s, msg, x + dx, start, w - dx, guild, None, None);
        out.push(Part {
            r: Rect::new(x, start, self.px(3.0), end - start),
            k: Pk::Box(c.accent, c.accent, 0),
            act: None,
        });
        end
    }
}

/// Asks Google Translate for the text in `to`. Gives the translation and the language it found.
fn fetch(text: &str, to: &str) -> Result<(String, String), String> {
    let host = "https://translate.googleapis.com".to_string();
    let host = TOUR.get().map_or(host, |port| format!("http://127.0.0.1:{port}"));
    let config = ureq::Agent::config_builder();
    let config = if TOUR.get().is_some() { config.proxy(None) } else { config };
    let agent = config
        .max_redirects(0)
        .user_agent("Mozilla/5.0")
        .https_only(host.starts_with("https:"))
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent();
    let mut res = agent
        .post(format!("{host}/translate_a/single"))
        .query("client", "gtx")
        .query("sl", "auto")
        .query("tl", to)
        .query("dt", "t")
        .send_form([("q", text)])
        .map_err(|_| "no connection to the translator".to_string())?;
    let status = res.status().as_u16();
    if matches!(status, 403 | 429 | 503) {
        return Err(REFUSED.into());
    }
    if status != 200 {
        return Err(format!("the translator answered {status}"));
    }
    let body = res.body_mut().with_config().limit(128 << 10).read_to_string().map_err(|e| e.to_string())?;
    // A page instead of an answer asks whether a person is there.
    if body.trim_start().starts_with('<') {
        return Err(REFUSED.into());
    }
    let got = parse(&body).ok_or_else(|| "the translator's answer couldn't be read".to_string())?;
    Ok(got)
}

/// Reads `[[["Hello","Hola",...],...],null,"es",...]`.
fn parse(body: &str) -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let parts = v.get(0)?.as_array()?;
    let text: String = parts.iter().map(|p| p.get(0)?.as_str()).collect::<Option<_>>()?;
    let from = v.get(2).and_then(|f| f.as_str()).unwrap_or("auto").to_string();
    let valid = from.len() <= 12 && !from.is_empty() && from.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (valid && !text.trim().is_empty() && text.len() <= 32 * 1024).then_some((text, from))
}

pub(crate) fn language(code: &str) -> String {
    let name = match code.split('-').next().unwrap_or(code) {
        "ar" => "Arabic",
        "bg" => "Bulgarian",
        "bn" => "Bengali",
        "cs" => "Czech",
        "da" => "Danish",
        "de" => "German",
        "el" => "Greek",
        "en" => "English",
        "es" => "Spanish",
        "et" => "Estonian",
        "fa" => "Persian",
        "fi" => "Finnish",
        "fil" | "tl" => "Filipino",
        "fr" => "French",
        "he" | "iw" => "Hebrew",
        "hi" => "Hindi",
        "hr" => "Croatian",
        "hu" => "Hungarian",
        "id" => "Indonesian",
        "it" => "Italian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "lt" => "Lithuanian",
        "lv" => "Latvian",
        "ms" => "Malay",
        "nl" => "Dutch",
        "no" | "nb" => "Norwegian",
        "pl" => "Polish",
        "pt" => "Portuguese",
        "ro" => "Romanian",
        "ru" => "Russian",
        "sk" => "Slovak",
        "sl" => "Slovenian",
        "sr" => "Serbian",
        "sv" => "Swedish",
        "th" => "Thai",
        "tr" => "Turkish",
        "uk" => "Ukrainian",
        "ur" => "Urdu",
        "vi" => "Vietnamese",
        "zh" => "Chinese",
        _ => return code.to_string(),
    };
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_translation_in_pieces() {
        let body = r#"[[["Hello, ","Hola, ",null,null,10],["how are you?","¿cómo estás?",null,null,10]],null,"es",null,null,null,1,[],[["es"],null,[1],["es"]]]"#;
        assert_eq!(parse(body), Some(("Hello, how are you?".into(), "es".into())));
    }

    #[test]
    fn a_broken_answer_cannot_replace_a_whole_draft() {
        assert!(parse(r#"[[["first"],[null],["last"]],null,"fr"]"#).is_none());
        assert!(parse(r#"[[["hello"]],null,"en&other"]"#).is_none());
    }

    #[test]
    fn a_refusal_is_waited_out_for_longer_each_time() {
        let (mut h, t) = (Hold::default(), Instant::now());
        let min = |n: u64| Duration::from_secs(n * 60);
        assert_eq!(h.left(t), None);
        h.refused(t);
        h.refused(t);
        assert_eq!(h.left(t), Some(min(2)));
        assert_eq!(h.left(t + min(2)), None);
        h.refused(t + min(2));
        assert_eq!(h.left(t + min(2)), Some(min(5)));
    }

    #[test]
    fn quiet_failures_back_off() {
        assert_eq!([1, 2, 3, 6, 20].map(quiet_wait), [5, 10, 20, 160, 160].map(Duration::from_secs));
    }

    #[test]
    fn a_flood_becomes_a_trickle() {
        let t = Instant::now();
        let mut b = Budget { left: BURST, at: t };
        assert_eq!((0..100).filter(|_| b.take(t, true).is_none()).count(), BURST as usize);
        assert_eq!(b.take(t, true), Some(REFILL));
        assert_eq!(b.take(t + REFILL, true), None);
        // A minute of nothing but messages.
        let more = (0..600).filter(|i| b.take(t + REFILL + Duration::from_millis(i * 100), true).is_none()).count();
        assert!(more <= 15, "{more}");
    }

    #[test]
    fn manual_requests_have_room_and_go_first() {
        let jobs = Jobs::default();
        let ticket = Arc::new(());
        let now = Instant::now();
        let job = |id, quiet| Job { id, ticket: Arc::downgrade(&ticket), ask: Default::default(), quiet };
        for _ in 0..QUIET_QUEUED {
            assert!(jobs.put(job(Some(1), Some(now))).is_ok());
        }
        assert!(jobs.put(job(Some(1), Some(now))).is_err());
        assert!(jobs.put(job(None, None)).is_ok());
        assert!(jobs.put(job(Some(2), None)).is_ok());
        assert_eq!(jobs.next(|_| None).unwrap().id, None);
        assert_eq!(jobs.next(|_| None).unwrap().id, Some(2));
        assert_eq!(jobs.next(|_| None).unwrap().id, Some(1));

        let mut b = Budget { left: BURST, at: now };
        for _ in 0..BURST - RESERVED {
            assert_eq!(b.take(now, false), None);
        }
        assert_eq!(b.take(now, false), Some(REFILL));
        assert_eq!(b.take(now, true), None);
        assert_eq!(b.take(now, false), Some(2 * REFILL));
    }

    #[test]
    fn refuses_an_odd_target() {
        let mut t = toml::Table::new();
        t.insert("translate_to".into(), "es&x=1".into());
        assert_eq!(target(&t), "en");
        t.insert("translate_to".into(), "pt-BR".into());
        assert_eq!(target(&t), "pt-BR");
    }

    #[test]
    fn keeps_the_channels_translated_as_messages_arrive() {
        let set: HashSet<Id> = [12, 345].into_iter().collect();
        let mut t = toml::Table::new();
        save_channels(&set, &mut t);
        assert_eq!(channels(&t), set);
    }

    #[test]
    fn knows_a_regional_language_is_the_same() {
        assert!(same_language("en", "en"));
        assert!(same_language("pt-BR", "pt"));
        assert!(!same_language("ja", "en"));
    }
}
